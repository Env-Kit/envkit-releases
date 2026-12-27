//! Packer (Electron's ai-ops/capabilities/packer.ts, packer-templates.ts and facts.ts): a Docker
//! setup rendered from the site's real stack, written into a sandbox, optionally reviewed by the
//! agent, and tested in Docker only when the user asks ("Test in Docker" on the report).
//! Not ported: the deeper Laravel checks after a Docker build (supervisor programs, Reverb
//! websockets: laravelPostChecks); a Docker test here proves the build and the HTTP answer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use super::{commit_and_diff, fix_prereqs, open_sandbox, run_fix_agent, runner, Ctx, Finding, RunAction, Stop, AGENT_RULES};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub pack: String,
    pub php_version: Option<String>,
    pub node_major: String,
    pub db: &'static str,
    pub redis: bool,
    pub queue: bool,
    pub scheduler: bool,
    pub php_extensions: Vec<String>,
    pub has_build_script: bool,
    pub package_manager: &'static str,
    pub has_lockfile: bool,
    pub next: bool,
    pub next_standalone: bool,
    pub has_start_script: bool,
    pub bedrock: bool,
    pub reverb: bool,
    pub horizon: bool,
    pub echo: bool,
}

pub type Read<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn disk_reader(root: &Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |rel| std::fs::read_to_string(root.join(rel)).ok()
}

fn json(text: Option<String>) -> Option<Value> {
    text.and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
}

pub fn uses_redis(env: &BTreeMap<String, String>) -> bool {
    ["CACHE_STORE", "CACHE_DRIVER", "QUEUE_CONNECTION", "SESSION_DRIVER", "BROADCAST_DRIVER"].iter().any(|k| env.get(*k).is_some_and(|v| v.eq_ignore_ascii_case("redis")))
        || env.get("REDIS_URL").is_some_and(|v| v.to_lowercase().starts_with("redis"))
}

pub fn db_kind(env: &BTreeMap<String, String>, pack: &str) -> &'static str {
    if pack == "wordpress" {
        return "mariadb";
    }
    let c = env.get("DB_CONNECTION").map(|s| s.to_lowercase()).unwrap_or_default();
    match c.as_str() {
        "mysql" => return "mysql",
        "mariadb" => return "mariadb",
        "pgsql" | "postgres" | "postgresql" => return "pgsql",
        "sqlite" => return "sqlite",
        _ => {}
    }
    if pack == "node" {
        let url = env.get("DATABASE_URL").map(|s| s.to_lowercase()).unwrap_or_default();
        return if url.starts_with("postgres") {
            "pgsql"
        } else if url.starts_with("mysql") {
            "mysql"
        } else {
            "none"
        };
    }
    if c.is_empty() {
        "mysql"
    } else {
        "none"
    }
}

/// "8.3.12" → "8.3".
pub fn php_minor(version: Option<&str>) -> Option<String> {
    let c = Regex::new(r"^(\d+)\.(\d+)").ok()?.captures(version?)?;
    Some(format!("{}.{}", &c[1], &c[2]))
}

pub fn node_major(engines_node: Option<&str>, nvmrc: Option<&str>) -> String {
    let digits = |s: &str| Regex::new(r"(\d+)").ok().and_then(|r| r.captures(s).map(|c| c[1].to_string()));
    let nv = nvmrc.unwrap_or("").trim().trim_start_matches('v').to_string();
    if let Some(d) = Regex::new(r"^(\d+)").ok().and_then(|r| r.captures(&nv).map(|c| c[1].to_string())) {
        return d;
    }
    if let Some(e) = engines_node.and_then(digits) {
        if e.parse::<u32>().is_ok_and(|n| n >= 18) {
            return e;
        }
    }
    "22".into()
}

/// PHP source without comments (a commented-out example doesn't count).
pub fn strip_php_comments(src: &str) -> String {
    let a = Regex::new(r"(?s)/\*.*?\*/").map(|r| r.replace_all(src, "").into_owned()).unwrap_or_else(|_| src.to_string());
    let b = Regex::new(r"(?m)(^|[^:])//.*$").map(|r| r.replace_all(&a, "$1").into_owned()).unwrap_or(a);
    Regex::new(r"(?m)^\s*#.*$").map(|r| r.replace_all(&b, "").into_owned()).unwrap_or(b)
}

/// packerFacts: what the templates need, from the site entry and its project files.
pub fn packer_facts(pack: &str, php_version: Option<&str>, site_queue: bool, site_scheduler: bool, site_reverb: bool, read: Read) -> Facts {
    let env = read(".env").map(|t| crate::sites::doctor::env_values(&t)).unwrap_or_default();
    let composer = json(read("composer.json"));
    let pkg = json(read("package.json"));
    let require = composer.as_ref().and_then(|c| c["require"].as_object().cloned()).unwrap_or_default();
    let mut deps = serde_json::Map::new();
    if let Some(p) = &pkg {
        for k in ["dependencies", "devDependencies"] {
            if let Some(o) = p[k].as_object() {
                deps.extend(o.clone());
            }
        }
    }
    let script = |n: &str| pkg.as_ref().is_some_and(|p| p["scripts"][n].as_str().is_some_and(|s| !s.is_empty()));
    let lock = [("pnpm-lock.yaml", "pnpm"), ("yarn.lock", "yarn"), ("bun.lock", "bun"), ("bun.lockb", "bun"), ("package-lock.json", "npm")].into_iter().find(|(f, _)| read(f).is_some());
    let next_config = ["next.config.js", "next.config.mjs", "next.config.ts", "next.config.cjs"].iter().find_map(|f| read(f)).unwrap_or_default();
    let broadcaster = env.get("BROADCAST_CONNECTION").or_else(|| env.get("BROADCAST_DRIVER")).map(|s| s.to_lowercase()).unwrap_or_default();
    let laravel = pack == "laravel";
    let reverb = laravel && (require.contains_key("laravel/reverb") || broadcaster == "reverb" || site_reverb);
    let horizon = laravel && require.contains_key("laravel/horizon");
    let schedule_in_code = laravel
        && (Regex::new(r"\bSchedule::").is_ok_and(|r| r.is_match(&strip_php_comments(&read("routes/console.php").unwrap_or_default())))
            || Regex::new(r"\$schedule->\w+\(").is_ok_and(|r| r.is_match(&strip_php_comments(&read("app/Console/Kernel.php").unwrap_or_default()))));
    Facts {
        pack: pack.into(),
        php_version: php_minor(php_version),
        node_major: node_major(pkg.as_ref().and_then(|p| p["engines"]["node"].as_str()), read(".nvmrc").or_else(|| read(".node-version")).as_deref()),
        db: db_kind(&env, pack),
        redis: uses_redis(&env),
        queue: site_queue || (laravel && (env.get("QUEUE_CONNECTION").map(String::as_str).unwrap_or("sync") != "sync" || horizon)),
        scheduler: site_scheduler || schedule_in_code,
        reverb,
        horizon,
        echo: deps.contains_key("laravel-echo"),
        php_extensions: require.keys().filter_map(|k| k.strip_prefix("ext-").map(str::to_lowercase)).collect(),
        has_build_script: script("build"),
        package_manager: lock.map(|l| l.1).unwrap_or("npm"),
        has_lockfile: lock.is_some(),
        next: deps.contains_key("next"),
        next_standalone: Regex::new(r#"output\s*:\s*['"]standalone['"]"#).is_ok_and(|r| r.is_match(&next_config)),
        has_start_script: script("start"),
        bedrock: read("web/wp-config.php").is_some(),
    }
}

pub fn describe_facts(f: &Facts) -> String {
    let mut parts: Vec<String> = vec![];
    if f.pack != "node" {
        if let Some(v) = &f.php_version {
            parts.push(format!("PHP {v}"));
        }
    }
    if f.pack == "node" || f.has_build_script {
        parts.push(format!("Node {}", f.node_major));
    }
    if f.next {
        parts.push(if f.next_standalone { "Next.js (standalone)" } else { "Next.js" }.into());
    }
    if let Some(db) = match f.db {
        "mysql" => Some("MySQL"),
        "mariadb" => Some("MariaDB"),
        "pgsql" => Some("PostgreSQL"),
        "sqlite" => Some("SQLite"),
        _ => None,
    } {
        parts.push(db.into());
    }
    if f.redis {
        parts.push("Redis".into());
    }
    if f.horizon {
        parts.push("Horizon".into());
    } else if f.queue {
        parts.push("queue worker".into());
    }
    if f.scheduler {
        parts.push("scheduler".into());
    }
    if f.reverb {
        parts.push("Reverb".into());
    }
    parts.join(" · ")
}

fn kind_name(pack: &str) -> &'static str {
    match pack {
        "node" => "Node.js",
        "laravel" => "Laravel",
        _ => "WordPress",
    }
}

pub fn packer_prompt(f: &Facts, files: &[String]) -> String {
    [
        format!("EnvKit generated a Docker setup for this {} project: {}.", kind_name(&f.pack), files.join(", ")),
        format!("Detected stack: {}.", describe_facts(f)),
        "Review it against the project and adjust only what this project needs to build and run (extra PHP extensions, build steps, the start command, paths).".into(),
        "Keep the image building with a plain `docker build .` and keep the exposed port.".into(),
        "Keep the supervisord program names and the nginx /app and /apps Reverb proxy as they are: EnvKit checks them after the build.".into(),
        String::new(),
        AGENT_RULES.into(),
    ]
    .join("\n")
}

// ── templates (packer-templates.ts) ──────────────────────────────────────────

pub const REVERB_INTERNAL_PORT: u16 = 8081;

pub fn laravel_programs(f: &Facts) -> Vec<&'static str> {
    let mut p = vec!["php-fpm", "nginx"];
    if f.horizon {
        p.push("horizon");
    } else if f.queue {
        p.push("queue");
    }
    if f.scheduler {
        p.push("scheduler");
    }
    if f.reverb {
        p.push("reverb");
    }
    p
}

const BUILT_IN_EXT: [&str; 28] = ["json", "pdo", "mbstring", "tokenizer", "ctype", "fileinfo", "openssl", "xml", "dom", "curl", "filter", "session", "simplexml", "sodium", "xmlwriter", "xmlreader", "libxml", "iconv", "hash", "pcre", "spl", "phar", "posix", "readline", "reflection", "standard", "zlib", "sqlite3"];

pub fn php_extension_list(f: &Facts) -> Vec<String> {
    let base: &[&str] = if f.pack == "wordpress" { &["mysqli", "pdo_mysql", "gd", "intl", "zip", "exif", "opcache"] } else { &["pdo_mysql", "pdo_pgsql", "mysqli", "bcmath", "gd", "intl", "zip", "opcache", "pcntl", "exif"] };
    let mut out: Vec<String> = vec![];
    let ok = |e: &str| !e.is_empty() && e.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    for e in base.iter().map(|s| s.to_string()).chain(f.redis.then(|| "redis".to_string())).chain(f.php_extensions.iter().filter(|e| ok(e)).cloned()) {
        if !out.contains(&e) && !BUILT_IN_EXT.contains(&e.as_str()) && e != "pdo_sqlite" {
            out.push(e);
        }
    }
    out
}

fn install_cmd(pm: &str, lock: bool) -> String {
    match pm {
        "pnpm" => format!("corepack enable && pnpm install {}", if lock { "--frozen-lockfile" } else { "" }).split_whitespace().collect::<Vec<_>>().join(" "),
        "yarn" => format!("corepack enable && yarn install {}", if lock { "--frozen-lockfile" } else { "" }).split_whitespace().collect::<Vec<_>>().join(" "),
        "bun" => format!("npm install -g bun && bun install{}", if lock { " --frozen-lockfile" } else { "" }),
        _ => if lock { "npm ci" } else { "npm install" }.into(),
    }
}

fn run_script(pm: &str, script: &str) -> String {
    match pm {
        "npm" => format!("npm run {script}"),
        "bun" => format!("bun run {script}"),
        other => format!("{other} run {script}"),
    }
}

const DOCKERIGNORE_COMMON: [&str; 11] = [".git", ".worktrees", "node_modules", ".env", ".env.*", "!.env.example", "*.log", ".DS_Store", ".idea", ".vscode", "docker-compose.override.yml"];

fn db_service(db: &str) -> Option<(String, Vec<&'static str>)> {
    let env = ["DB_HOST: db", "DB_DATABASE: app", "DB_USERNAME: app", "DB_PASSWORD: secret"];
    match db {
        "mysql" | "mariadb" => {
            let image = if db == "mariadb" { "mariadb:11" } else { "mysql:8.4" };
            let block = format!("  db:\n    image: {image}\n    environment:\n      MYSQL_DATABASE: app\n      MYSQL_USER: app\n      MYSQL_PASSWORD: secret\n      MYSQL_ROOT_PASSWORD: secret\n    volumes:\n      - db-data:/var/lib/mysql\n");
            Some((block, vec![env[0], "DB_PORT: \"3306\"", env[1], env[2], env[3]]))
        }
        "pgsql" => {
            let block = "  db:\n    image: postgres:16-alpine\n    environment:\n      POSTGRES_DB: app\n      POSTGRES_USER: app\n      POSTGRES_PASSWORD: secret\n    volumes:\n      - db-data:/var/lib/postgresql/data\n".to_string();
            Some((block, vec![env[0], "DB_PORT: \"5432\"", env[1], env[2], env[3]]))
        }
        _ => None,
    }
}

fn program(name: &str, command: &str, env: &str, as_www: bool, stop_wait: u32) -> String {
    format!(
        "\n[program:{name}]\ncommand={command}\nautostart=%(ENV_{env})s\nautorestart=true\n{}stopasgroup=true\nkillasgroup=true\nstopwaitsecs={stop_wait}\nstdout_logfile=/dev/stdout\nstdout_logfile_maxbytes=0\nstderr_logfile=/dev/stderr\nstderr_logfile_maxbytes=0\n",
        if as_www { "user=www-data\n" } else { "" }
    )
}

fn laravel(f: &Facts) -> Vec<(String, String)> {
    let php = f.php_version.clone().unwrap_or_else(|| "8.3".into());
    let node = &f.node_major;
    let exts = php_extension_list(f).join(" ");
    let assets = f.has_build_script;
    let r = REVERB_INTERNAL_PORT;
    let vite_args: Vec<&str> = if f.reverb { vec!["VITE_REVERB_APP_KEY", "VITE_REVERB_HOST", "VITE_REVERB_PORT", "VITE_REVERB_SCHEME"] } else { vec![] };
    let runs = format!(
        "{}{}{}",
        if f.queue || f.horizon { format!(", {}", if f.horizon { "Horizon" } else { "the queue worker" }) } else { String::new() },
        if f.scheduler { ", the scheduler" } else { "" },
        if f.reverb { ", Reverb (websockets on the same port via nginx)" } else { "" }
    );
    let assets_stage = if assets {
        format!(
            "\nFROM node:{node}-alpine AS assets\nWORKDIR /app\n{}{}COPY package*.json pnpm-lock.yaml* yarn.lock* bun.lock* ./\nRUN {}\nCOPY . .\nRUN {}\n",
            vite_args.iter().map(|a| format!("ARG {a}")).collect::<Vec<_>>().join("\n"),
            if vite_args.is_empty() { "" } else { "\n" },
            install_cmd(f.package_manager, f.has_lockfile),
            run_script(f.package_manager, "build")
        )
    } else {
        String::new()
    };
    let reverb_env = if f.reverb {
        format!("# The app publishes to Reverb inside the container; browsers reach it through nginx (/app, /apps).\nENV REVERB_SERVER_HOST=127.0.0.1 REVERB_SERVER_PORT={r} REVERB_HOST=127.0.0.1 REVERB_PORT={r} REVERB_SCHEME=http BROADCAST_CONNECTION=reverb\n")
    } else {
        String::new()
    };
    let dockerfile = format!(
        "# syntax=docker/dockerfile:1\n# Generated by EnvKit Packer for a Laravel app (PHP {php}).\n# One image runs everything under supervisord: nginx + php-fpm{runs}.\n\nFROM composer:2 AS vendor\nWORKDIR /app\nCOPY composer.json composer.lock* ./\nRUN composer install --no-dev --no-scripts --no-autoloader --prefer-dist --no-interaction --ignore-platform-reqs\nCOPY . .\nRUN composer dump-autoload --optimize --no-dev --no-scripts\n{assets_stage}\nFROM php:{php}-fpm-alpine\nWORKDIR /var/www/html\nADD --chmod=0755 https://github.com/mlocati/docker-php-extension-installer/releases/latest/download/install-php-extensions /usr/local/bin/\nRUN apk add --no-cache nginx supervisor \\\n && install-php-extensions {exts}\nCOPY docker/nginx.conf /etc/nginx/http.d/default.conf\nCOPY docker/supervisord.conf /etc/supervisord.conf\nCOPY --chmod=0755 docker/entrypoint.sh /usr/local/bin/entrypoint\nCOPY --from=vendor /app /var/www/html\n{}RUN mkdir -p storage/framework/cache storage/framework/sessions storage/framework/views storage/logs bootstrap/cache \\\n && chown -R www-data:www-data storage bootstrap/cache database\n{reverb_env}EXPOSE 8080\nCMD [\"/usr/local/bin/entrypoint\"]\n",
        if assets { "COPY --from=assets /app/public/build /var/www/html/public/build\n" } else { "" }
    );
    let reverb_locations = if f.reverb {
        format!("\n    # Reverb (Pusher protocol): websocket on /app/{{key}}, HTTP API on /apps/{{id}}.\n    location ^~ /app/ {{\n        proxy_http_version 1.1;\n        proxy_set_header Host $http_host;\n        proxy_set_header Scheme $scheme;\n        proxy_set_header SERVER_PORT $server_port;\n        proxy_set_header REMOTE_ADDR $remote_addr;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection \"Upgrade\";\n        proxy_read_timeout 3600s;\n        proxy_pass http://127.0.0.1:{r};\n    }}\n\n    location ^~ /apps/ {{\n        proxy_http_version 1.1;\n        proxy_set_header Host $http_host;\n        proxy_pass http://127.0.0.1:{r};\n    }}\n")
    } else {
        String::new()
    };
    let nginx = format!(
        "server {{\n    listen 8080;\n    root /var/www/html/public;\n    index index.php;\n    client_max_body_size 64m;\n{reverb_locations}\n    location / {{\n        try_files $uri $uri/ /index.php?$query_string;\n    }}\n\n    location ~ \\.php$ {{\n        fastcgi_pass 127.0.0.1:9000;\n        fastcgi_param SCRIPT_FILENAME $realpath_root$fastcgi_script_name;\n        include fastcgi_params;\n    }}\n\n    location ~ /\\.(?!well-known) {{\n        deny all;\n    }}\n}}\n"
    );
    let workers = if f.horizon {
        program("horizon", "php /var/www/html/artisan horizon", "RUN_QUEUE", true, 60)
    } else if f.queue {
        program("queue", "php /var/www/html/artisan queue:work --sleep=3 --tries=3 --max-time=3600", "RUN_QUEUE", true, 60)
    } else {
        String::new()
    };
    let supervisor = format!(
        "[supervisord]\nnodaemon=true\nuser=root\nlogfile=/dev/null\nlogfile_maxbytes=0\npidfile=/run/supervisord.pid\n\n[unix_http_server]\nfile=/run/supervisor.sock\nchmod=0700\n\n[rpcinterface:supervisor]\nsupervisor.rpcinterface_factory = supervisor.rpcinterface:make_main_rpcinterface\n\n[supervisorctl]\nserverurl=unix:///run/supervisor.sock\n{}{}{workers}{}{}",
        program("php-fpm", "php-fpm -F", "RUN_WEB", false, 10),
        program("nginx", "nginx -g \"daemon off;\"", "RUN_WEB", false, 10),
        if f.scheduler { program("scheduler", "php /var/www/html/artisan schedule:work", "RUN_SCHEDULER", true, 10) } else { String::new() },
        if f.reverb { program("reverb", &format!("php /var/www/html/artisan reverb:start --host=127.0.0.1 --port={r}"), "RUN_REVERB", true, 10) } else { String::new() }
    );
    let default_db = if f.db == "sqlite" || f.db == "none" { "sqlite" } else { f.db };
    let entrypoint = format!(
        "#!/bin/sh\n# Generated by EnvKit Packer: prepare the app, then supervise everything.\n# Turn a part off with RUN_WEB / RUN_QUEUE / RUN_SCHEDULER / RUN_REVERB=false.\nset -e\ncd /var/www/html\nexport RUN_WEB=\"${{RUN_WEB:-true}}\" RUN_QUEUE=\"${{RUN_QUEUE:-true}}\" RUN_SCHEDULER=\"${{RUN_SCHEDULER:-true}}\" RUN_REVERB=\"${{RUN_REVERB:-true}}\"\nif [ \"${{DB_CONNECTION:-{default_db}}}\" = \"sqlite\" ]; then\n  touch database/database.sqlite\nfi\nif [ \"${{RUN_MIGRATIONS:-true}}\" = \"true\" ]; then\n  # The database container may still be starting: retry for ~40 s.\n  n=0\n  until php artisan migrate --force --no-interaction; do\n    n=$((n + 1))\n    if [ \"$n\" -ge 20 ]; then echo \"EnvKit: migrations skipped (database not reachable)\"; break; fi\n    sleep 2\n  done\nfi\nchown -R www-data:www-data storage bootstrap/cache database\nexec supervisord -c /etc/supervisord.conf\n"
    );
    let db = db_service(f.db);
    let mut env: Vec<String> = vec!["APP_ENV: production".into(), "APP_DEBUG: \"false\"".into(), "APP_KEY: ${APP_KEY:?set APP_KEY in .env (php artisan key:generate --show)}".into(), "LOG_CHANNEL: stderr".into()];
    if let Some((_, e)) = &db {
        env.push(format!("DB_CONNECTION: {}", if f.db == "mariadb" { "mariadb" } else { f.db }));
        env.extend(e.iter().map(|s| s.to_string()));
    }
    if f.redis {
        env.extend(["REDIS_HOST: redis", "CACHE_STORE: redis", "QUEUE_CONNECTION: redis", "SESSION_DRIVER: redis"].map(String::from));
    }
    if f.reverb {
        env.extend(["REVERB_APP_ID: ${REVERB_APP_ID:?set REVERB_APP_ID}", "REVERB_APP_KEY: ${REVERB_APP_KEY:?set REVERB_APP_KEY}", "REVERB_APP_SECRET: ${REVERB_APP_SECRET:?set REVERB_APP_SECRET}"].map(String::from));
    }
    let build = if f.reverb && assets {
        "    build:\n      context: .\n      args:\n        # Baked into the JS bundle: where browsers connect (this app's own host and port).\n        VITE_REVERB_APP_KEY: ${REVERB_APP_KEY}\n        VITE_REVERB_HOST: ${PUBLIC_HOST:-localhost}\n        VITE_REVERB_PORT: ${PUBLIC_PORT:-${APP_PORT:-8080}}\n        VITE_REVERB_SCHEME: ${PUBLIC_SCHEME:-http}\n".to_string()
    } else {
        "    build: .\n".to_string()
    };
    let deps: Vec<&str> = [db.as_ref().map(|_| "db"), f.redis.then_some("redis")].into_iter().flatten().collect();
    let depends_on = if deps.is_empty() { String::new() } else { format!("    depends_on:\n{}\n", deps.iter().map(|d| format!("      - {d}")).collect::<Vec<_>>().join("\n")) };
    let programs = laravel_programs(f)[2..].join(", ");
    let compose = format!(
        "# Generated by EnvKit Packer. Start with: docker compose up --build\n# The app container also runs {} (supervisord).\nservices:\n  app:\n{build}    ports:\n      - \"${{APP_PORT:-8080}}:8080\"\n    environment:\n{}\n{depends_on}{}{}{}",
        if programs.is_empty() { "only the web server" } else { &programs },
        env.iter().map(|e| format!("      {e}")).collect::<Vec<_>>().join("\n"),
        db.as_ref().map(|d| d.0.as_str()).unwrap_or(""),
        if f.redis { "  redis:\n    image: redis:7-alpine\n" } else { "" },
        if db.is_some() { "volumes:\n  db-data:\n" } else { "" }
    );
    let ignore: Vec<&str> = DOCKERIGNORE_COMMON.iter().copied().chain(["vendor", "database/*.sqlite", "database/*.sqlite-*", "public/build", "public/hot", "storage/logs/*", "storage/framework/cache/*", "storage/framework/sessions/*", "storage/framework/views/*", "bootstrap/cache/*.php"]).collect();
    vec![
        ("Dockerfile".into(), dockerfile),
        ("docker-compose.yml".into(), compose),
        ("docker/nginx.conf".into(), nginx),
        ("docker/supervisord.conf".into(), supervisor),
        ("docker/entrypoint.sh".into(), entrypoint),
        (".dockerignore".into(), format!("{}\n", ignore.join("\n"))),
    ]
}

fn wordpress(f: &Facts) -> Vec<(String, String)> {
    let php = f.php_version.clone().unwrap_or_else(|| "8.3".into());
    let exts = php_extension_list(f).join(" ");
    let docroot = if f.bedrock { "/var/www/html/web" } else { "/var/www/html" };
    let dockerfile = format!(
        "# syntax=docker/dockerfile:1\n# Generated by EnvKit Packer for WordPress (PHP {php}).\nFROM php:{php}-apache\nADD --chmod=0755 https://github.com/mlocati/docker-php-extension-installer/releases/latest/download/install-php-extensions /usr/local/bin/\nRUN install-php-extensions {exts} \\\n && a2enmod rewrite expires headers\nENV APACHE_DOCUMENT_ROOT={docroot}\nRUN sed -ri -e 's!/var/www/html!${{APACHE_DOCUMENT_ROOT}}!g' /etc/apache2/sites-available/*.conf \\\n && sed -ri -e 's!AllowOverride None!AllowOverride All!g' /etc/apache2/apache2.conf\nWORKDIR /var/www/html\n{}COPY . /var/www/html\n{}RUN chown -R www-data:www-data /var/www/html\nEXPOSE 80\n",
        if f.bedrock { "COPY --from=composer:2 /usr/bin/composer /usr/bin/composer\n" } else { "" },
        if f.bedrock { "RUN composer install --no-dev --prefer-dist --no-interaction --optimize-autoloader\n" } else { "" }
    );
    let compose = format!(
        "# Generated by EnvKit Packer. Start with: docker compose up --build\n# wp-config.php must read the database from the environment (DB_HOST=db) inside Docker.\nservices:\n  app:\n    build: .\n    ports:\n      - \"${{APP_PORT:-8080}}:80\"\n    environment:\n      WORDPRESS_DB_HOST: db\n      WORDPRESS_DB_NAME: app\n      WORDPRESS_DB_USER: app\n      WORDPRESS_DB_PASSWORD: secret\n    depends_on:\n      - db\n    volumes:\n      - uploads:{docroot}/{}/uploads\n  db:\n    image: mariadb:11\n    environment:\n      MYSQL_DATABASE: app\n      MYSQL_USER: app\n      MYSQL_PASSWORD: secret\n      MYSQL_ROOT_PASSWORD: secret\n    volumes:\n      - db-data:/var/lib/mysql\nvolumes:\n  db-data:\n  uploads:\n",
        if f.bedrock { "app" } else { "wp-content" }
    );
    let ignore: Vec<&str> = DOCKERIGNORE_COMMON.iter().copied().chain(["wp-content/uploads", "web/app/uploads", "wp-content/cache", "debug.log", "php_error.log"]).collect();
    vec![("Dockerfile".into(), dockerfile), ("docker-compose.yml".into(), compose), (".dockerignore".into(), format!("{}\n", ignore.join("\n")))]
}

fn node(f: &Facts) -> Vec<(String, String)> {
    let nm = &f.node_major;
    let install = install_cmd(f.package_manager, f.has_lockfile);
    let lock_copy = "COPY package*.json pnpm-lock.yaml* yarn.lock* bun.lock* ./";
    let dockerfile = if f.next && f.next_standalone {
        format!(
            "# syntax=docker/dockerfile:1\n# Generated by EnvKit Packer for a Next.js app (standalone output).\nFROM node:{nm}-alpine AS deps\nWORKDIR /app\n{lock_copy}\nRUN {install}\n\nFROM node:{nm}-alpine AS build\nWORKDIR /app\nCOPY --from=deps /app/node_modules ./node_modules\nCOPY . .\nENV NEXT_TELEMETRY_DISABLED=1\nRUN {}\n\nFROM node:{nm}-alpine\nWORKDIR /app\nENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 PORT=3000 HOSTNAME=0.0.0.0\nCOPY --from=build /app/public ./public\nCOPY --from=build /app/.next/standalone ./\nCOPY --from=build /app/.next/static ./.next/static\nEXPOSE 3000\nCMD [\"node\", \"server.js\"]\n",
            run_script(f.package_manager, "build")
        )
    } else {
        let start = if f.has_start_script {
            if f.package_manager == "npm" {
                "[\"npm\",\"start\"]".to_string()
            } else {
                format!("[\"{}\",\"start\"]", f.package_manager)
            }
        } else {
            "[\"node\", \"index.js\"]".to_string()
        };
        format!(
            "# syntax=docker/dockerfile:1\n# Generated by EnvKit Packer for a Node.js app.\nFROM node:{nm}-alpine\nWORKDIR /app\n{lock_copy}\nRUN {install}\nCOPY . .\n{}ENV NODE_ENV=production PORT=3000 HOSTNAME=0.0.0.0\nEXPOSE 3000\nCMD {start}\n",
            if f.has_build_script { format!("RUN {}\n", run_script(f.package_manager, "build")) } else { String::new() }
        )
    };
    let db = db_service(f.db);
    let depends = if db.is_some() || f.redis { format!("    depends_on:\n{}{}", if db.is_some() { "      - db\n" } else { "" }, if f.redis { "      - redis\n" } else { "" }) } else { String::new() };
    let compose = format!(
        "# Generated by EnvKit Packer. Start with: docker compose up --build\nservices:\n  app:\n    build: .\n    ports:\n      - \"${{APP_PORT:-3000}}:3000\"\n{depends}{}{}{}",
        db.as_ref().map(|d| d.0.as_str()).unwrap_or(""),
        if f.redis { "  redis:\n    image: redis:7-alpine\n" } else { "" },
        if db.is_some() { "volumes:\n  db-data:\n" } else { "" }
    );
    let ignore: Vec<&str> = DOCKERIGNORE_COMMON.iter().copied().chain([".next", "dist", "build", "coverage"]).collect();
    vec![("Dockerfile".into(), dockerfile), ("docker-compose.yml".into(), compose), (".dockerignore".into(), format!("{}\n", ignore.join("\n")))]
}

pub fn render_docker_setup(f: &Facts) -> Vec<(String, String)> {
    match f.pack.as_str() {
        "laravel" => laravel(f),
        "wordpress" => wordpress(f),
        _ => node(f),
    }
}

pub fn container_port(pack: &str) -> u16 {
    match pack {
        "laravel" => 8080,
        "wordpress" => 80,
        _ => 3000,
    }
}

/// A unified-diff-ish preview of new files (when there's no sandbox to diff).
pub fn preview_diff(files: &[(String, String)]) -> String {
    files
        .iter()
        .map(|(rel, content)| {
            let lines: Vec<&str> = content.strip_suffix('\n').unwrap_or(content).split('\n').collect();
            let mut out = vec![format!("diff --git a/{rel} b/{rel}"), "new file".into(), "--- /dev/null".into(), format!("+++ b/{rel}"), format!("@@ -0,0 +1,{} @@", lines.len())];
            out.extend(lines.iter().map(|l| format!("+{l}")));
            out.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn docker_test_action() -> RunAction {
    RunAction { id: "docker-test".into(), label: "Test in Docker".into(), kind: "docker-verify".into(), service: String::new() }
}

/// dockerBinary: `docker` on the agent PATH (or Docker Desktop's bundled CLI on macOS).
fn docker_binary() -> Option<PathBuf> {
    let extra = if runner::seam_dirs().is_none() { vec!["/Applications/Docker.app/Contents/Resources/bin".to_string()] } else { vec![] };
    runner::find_on_path("docker", &runner::search_path(&extra))
}

pub fn needs_compose(f: &Facts) -> bool {
    f.redis || matches!(f.db, "mysql" | "mariadb" | "pgsql")
}

fn facts_for(ctx: &Ctx, dir: &Path) -> Facts {
    let php = if ctx.pack == "node" { None } else { ctx.engine.php_cli(ctx.site.php.as_deref()).ok().and_then(|_| php_version_of(ctx)) };
    let queue = ctx.site.queue_workers.iter().any(|w| w["enabled"] != false);
    let reverb = ctx.site.reverb.as_ref().is_some_and(|r| r["enabled"] == true);
    let read = disk_reader(dir);
    packer_facts(ctx.pack, php.as_deref(), queue, ctx.site.scheduler_enabled(), reverb, &read)
}

/// The PHP version the site runs on (its pin when installed, else the default).
fn php_version_of(ctx: &Ctx) -> Option<String> {
    let all = ctx.engine.php_versions_all();
    let pinned = ctx.site.php.as_deref().and_then(|p| crate::sites::doctor::pin_match(&all.iter().map(|(v, _)| v.clone()).collect::<Vec<_>>(), p).cloned());
    pinned.or_else(|| all.last().map(|(v, _)| v.clone()))
}

pub async fn run(ctx: &Ctx) -> Result<(), Stop> {
    ctx.step("plan", "running", Some("Reading the stack…"));
    let facts = facts_for(ctx, &ctx.site.root);
    let files = render_docker_setup(&facts);
    let names: Vec<String> = files.iter().map(|f| f.0.clone()).collect();
    ctx.step("plan", "done", Some(&describe_facts(&facts)));
    for n in &names {
        let exists = ctx.site.root.join(n).exists();
        ctx.finding(Finding { kind: "info".into(), target: n.clone(), message: if exists { "Replaces the existing file." } else { "New file." }.into(), ..Default::default() });
    }
    let (git, _, reason) = fix_prereqs(ctx, false);
    let git = match git {
        Some(g) if reason.is_none() => g,
        _ => {
            for s in ["sandbox", "generate", "verify"] {
                ctx.step(s, "skipped", if s == "sandbox" { reason.as_deref() } else { None });
            }
            ctx.set(|r| {
                r.diff = Some(preview_diff(&files));
                r.outcome = Some("analyzed".into());
                r.summary = Some(format!("Here is the Docker setup for this site. {}", reason.clone().unwrap_or_default()).trim().to_string());
            });
            return Ok(());
        }
    };
    let sb = open_sandbox(ctx, &git).await?;
    ctx.step("generate", "running", Some(&format!("Writing {}…", names.join(", "))));
    for (rel, content) in &files {
        let p = sb.dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Stop::Failed(e.to_string()))?;
        }
        std::fs::write(&p, content).map_err(|e| Stop::Failed(e.to_string()))?;
    }
    let picked = ctx.settings["agent"].as_str().unwrap_or("claudeCode").to_string();
    let agent = ctx.agent_installed(&picked).then_some(picked);
    if let Some(a) = &agent {
        ctx.step("generate", "running", Some("The agent is reviewing the setup for this project…"));
        let res = run_fix_agent(ctx, a, &sb.dir, &packer_prompt(&facts, &names)).await?;
        if !res.ok {
            ctx.activity("note", &format!("Agent review skipped: {}", res.error.unwrap_or_else(|| "failed".into())));
        }
    }
    commit_and_diff(ctx, &git, &sb, "EnvKit Packer: add Docker setup").await?;
    let files_n = ctx.run().and_then(|r| r.diff_stat.map(|d| d.files)).unwrap_or(names.len() as u64);
    ctx.step("generate", "done", Some(&format!("{files_n} files{}", if agent.is_some() { " · reviewed by the agent" } else { "" })));
    // Packer only writes the files. Building and running them is the user's call.
    ctx.step("verify", "skipped", Some("Not run — use “Test in Docker” on the report if you want to try it"));
    let docker = docker_binary().is_some();
    ctx.set(|r| r.actions = if docker { vec![docker_test_action()] } else { vec![] });
    if !docker {
        ctx.evidence(false, "Docker isn't installed — install it to test this setup");
    }
    ctx.set(|r| {
        r.outcome = Some("unverified".into());
        r.summary = Some(format!("Generated a Docker setup ({}). Nothing was built or run — review the files, merge them, or test them in Docker first.", describe_facts(&facts)));
    });
    Ok(())
}

fn tail(r: &runner::CmdResult, n: usize) -> String {
    let src = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
    let lines: Vec<&str> = src.trim().split('\n').collect();
    let t = lines[lines.len().saturating_sub(n)..].join(" ");
    let cut = t.len().saturating_sub(500);
    t.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| t[i..].to_string()).unwrap_or_default()
}

async fn docker<'a>(docker: &Path, args: &[&str], cwd: Option<&'a Path>, env: &[(String, String)], secs: u64, ctx: &Ctx, on_line: Option<&'a mut (dyn FnMut(&str) + Send + 'a)>) -> runner::CmdResult {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    runner::run_command(docker, &args, runner::CmdOpts { cwd, env: env.to_vec(), timeout: Some(Duration::from_secs(secs)), cancel: Some(ctx.cancel.clone()), on_line, ..Default::default() }).await
}

async fn wait_for_http(ctx: &Ctx, port: u16, seconds: u32) -> Result<u16, Stop> {
    let get = move || async move { tokio::task::spawn_blocking(move || super::doctor::local_get(port, "/", "localhost", Duration::from_secs(10)).0).await.unwrap_or(0) };
    let mut status = 0;
    for _ in 0..seconds {
        if status != 0 {
            break;
        }
        ctx.check()?;
        tokio::time::sleep(Duration::from_secs(1)).await;
        status = get().await;
    }
    // A 5xx right after start is often the app still warming up / migrating.
    for _ in 0..10 {
        if status < 500 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let s = get().await;
        if s != 0 {
            status = s;
        }
    }
    Ok(status)
}

fn random_key() -> String {
    let mut k = [0u8; 32];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut k);
    use base64_lite::encode;
    format!("base64:{}", encode(&k))
}

mod base64_lite {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    pub fn encode(b: &[u8]) -> String {
        let mut out = String::new();
        for c in b.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}

/// The optional Docker test of a Packer run's worktree: build and run, check it answers HTTP.
pub async fn test_in_docker(ctx: &Ctx) -> Result<(), Stop> {
    let dir = ctx.run().and_then(|r| r.worktree).map(PathBuf::from).filter(|d| d.exists()).ok_or_else(|| Stop::Failed("The generated files are gone (merged or discarded), so there is nothing to test.".into()))?;
    ctx.step("verify", "running", Some("Checking Docker…"));
    let facts = facts_for(ctx, &dir);
    let bin = docker_binary();
    let ready = match &bin {
        Some(b) => {
            let r = docker(b, &["info", "--format", "{{.ServerVersion}}"], None, &[], 20, ctx, None).await;
            r.code == Some(0) && !r.stdout.trim().is_empty()
        }
        None => false,
    };
    ctx.check()?;
    let Some(bin) = bin.filter(|_| ready) else {
        let detail = if docker_binary().is_some() { "Docker is installed but not running — start it and try again" } else { "Docker isn't installed" };
        ctx.step("verify", "failed", Some(detail));
        ctx.evidence(false, detail);
        ctx.set(|r| {
            r.outcome = Some("unverified".into());
            r.summary = Some(format!("{detail}. The generated files are unchanged."));
        });
        return Ok(());
    };
    let project = format!("envkit-packer-{}", ctx.id.to_lowercase());
    let compose = needs_compose(&facts);
    ctx.step("verify", "running", Some(if compose { "docker compose up --build (app + services)…" } else { "docker build…" }));
    let mut on_build = |line: &str| {
        if let Some(c) = Regex::new(r"^\s*#\d+ \[[^\]]+\] (.+)$").ok().and_then(|r| r.captures(line)) {
            ctx.activity("build", &c[1].chars().take(200).collect::<String>());
        }
    };
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).ok().and_then(|l| l.local_addr().ok()).map(|a| a.port()).unwrap_or(0);
    let (built, status, detail) = if compose {
        let env = vec![("DOCKER_BUILDKIT".to_string(), "1".to_string()), ("COMPOSE_PROJECT_NAME".into(), project.clone()), ("APP_PORT".into(), port.to_string()), ("APP_KEY".into(), random_key())];
        let up = docker(&bin, &["compose", "-p", &project, "up", "-d", "--build", "--quiet-pull"], Some(&dir), &env, 40 * 60, ctx, Some(&mut on_build)).await;
        let out = if up.code != Some(0) {
            let text = format!("{}{}", up.stderr, up.stdout);
            let built = !Regex::new(r"(?i)failed to solve|ERROR \[|error building|failed to build").is_ok_and(|r| r.is_match(&text));
            (built, 0, format!("docker compose up failed: {}", tail(&up, 4)))
        } else {
            let status = wait_for_http(ctx, port, 60).await;
            match status {
                Ok(s) if s == 0 || s >= 500 => {
                    let logs = docker(&bin, &["compose", "-p", &project, "logs", "--tail", "15", "app"], Some(&dir), &env, 30, ctx, None).await;
                    (true, s, if s > 0 { format!("The app answers HTTP {s}: {}", tail(&logs, 3)) } else { format!("The app never answered HTTP: {}", tail(&logs, 3)) })
                }
                Ok(s) => (true, s, format!("docker compose up works and the app answers HTTP {s}")),
                Err(e) => {
                    let _ = docker(&bin, &["compose", "-p", &project, "down", "-v", "--rmi", "local", "--remove-orphans"], Some(&dir), &env, 300, ctx, None).await;
                    return Err(e);
                }
            }
        };
        let _ = docker(&bin, &["compose", "-p", &project, "down", "-v", "--rmi", "local", "--remove-orphans"], Some(&dir), &env, 300, ctx, None).await;
        out
    } else {
        let env = vec![("DOCKER_BUILDKIT".to_string(), "1".to_string())];
        let build = docker(&bin, &["build", "--progress=plain", "-t", &project, "."], Some(&dir), &env, 30 * 60, ctx, Some(&mut on_build)).await;
        ctx.check()?;
        if build.code != Some(0) {
            (false, 0, format!("docker build failed: {}", tail(&build, 4)))
        } else {
            let name = format!("{project}-check");
            let publish = format!("127.0.0.1:{port}:{}", container_port(ctx.pack));
            let mut args = vec!["run", "-d", "--name", &name, "-p", &publish];
            let key = format!("APP_KEY={}", random_key());
            if ctx.pack == "laravel" {
                args.extend(["-e", &key, "-e", "LOG_CHANNEL=stderr"]);
            }
            args.push(&project);
            let run = docker(&bin, &args, None, &[], 60, ctx, None).await;
            let out = if run.code != Some(0) {
                (true, 0, format!("The image built but did not start: {}", tail(&run, 4)))
            } else {
                match wait_for_http(ctx, port, 60).await {
                    Ok(s) if s == 0 || s >= 500 => {
                        let logs = docker(&bin, &["logs", "--tail", "15", &name], None, &[], 15, ctx, None).await;
                        (true, s, if s > 0 { format!("The app answers HTTP {s}: {}", tail(&logs, 3)) } else { format!("The container never answered HTTP: {}", tail(&logs, 3)) })
                    }
                    Ok(s) => (true, s, format!("The container starts and answers HTTP {s}")),
                    Err(e) => (true, 0, format!("{e:?}")),
                }
            };
            let _ = docker(&bin, &["rm", "-f", &name], None, &[], 30, ctx, None).await;
            let _ = docker(&bin, &["image", "rm", "-f", &project], None, &[], 60, ctx, None).await;
            out
        }
    };
    ctx.check()?;
    ctx.evidence(built, if built { "The image builds" } else { "The image does not build" });
    if built {
        ctx.evidence(status > 0 && status < 500, &detail);
    }
    if !built || status == 0 {
        ctx.step("verify", "failed", Some(&detail));
        ctx.set(|r| {
            r.outcome = Some("failed".into());
            r.summary = Some(format!("The Docker setup didn't work: {detail}"));
        });
        return Ok(());
    }
    if status >= 500 {
        ctx.step("verify", "done", Some(&detail));
        ctx.set(|r| {
            r.outcome = Some("unverified".into());
            r.summary = Some(format!("The image builds and runs, but the app answers HTTP {status} inside Docker — it likely needs configuration (database, .env values). See the evidence."));
        });
        return Ok(());
    }
    ctx.step("verify", "done", Some(&detail));
    ctx.set(|r| {
        r.outcome = Some("verified".into());
        r.summary = Some(format!("Verified in Docker — the image builds and the app answers HTTP {status}. Stack: {}.", describe_facts(&facts)));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(files: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |rel| files.iter().find(|(f, _)| *f == rel).map(|(_, c)| c.to_string())
    }

    #[test]
    fn laravel_facts_and_files() {
        let r = reader(&[
            (".env", "DB_CONNECTION=pgsql\nQUEUE_CONNECTION=redis\nCACHE_STORE=redis\n"),
            ("composer.json", r#"{"require":{"php":"^8.2","laravel/horizon":"^5","ext-intl":"*","ext-json":"*"}}"#),
            ("package.json", r#"{"scripts":{"build":"vite build"},"devDependencies":{"vite":"5"}}"#),
            ("package-lock.json", "{}"),
            ("routes/console.php", "<?php\n// Schedule::command('x');\nSchedule::command('inspire')->hourly();\n"),
        ]);
        let f = packer_facts("laravel", Some("8.3.12"), false, false, false, &r);
        assert_eq!((f.php_version.as_deref(), f.db, f.redis, f.queue, f.horizon, f.scheduler), (Some("8.3"), "pgsql", true, true, true, true));
        assert_eq!(describe_facts(&f), "PHP 8.3 · Node 22 · PostgreSQL · Redis · Horizon · scheduler");
        let files = render_docker_setup(&f);
        let names: Vec<&str> = files.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names, vec!["Dockerfile", "docker-compose.yml", "docker/nginx.conf", "docker/supervisord.conf", "docker/entrypoint.sh", ".dockerignore"]);
        assert!(files[0].1.contains("install-php-extensions pdo_mysql pdo_pgsql mysqli bcmath gd intl zip opcache pcntl exif redis\n"), "{}", files[0].1);
        assert!(files[0].1.contains("# One image runs everything under supervisord: nginx + php-fpm, Horizon, the scheduler.\n"));
        assert!(files[0].1.contains("FROM node:22-alpine AS assets\nWORKDIR /app\nCOPY package*.json"));
        assert!(files[1].1.contains("# The app container also runs horizon, scheduler (supervisord).\n"));
        assert!(files[1].1.contains("      DB_CONNECTION: pgsql\n      DB_HOST: db\n      DB_PORT: \"5432\"\n"));
        assert!(files[1].1.contains("    depends_on:\n      - db\n      - redis\n  db:\n    image: postgres:16-alpine\n"));
        assert!(files[3].1.contains("[program:horizon]\ncommand=php /var/www/html/artisan horizon\nautostart=%(ENV_RUN_QUEUE)s\nautorestart=true\nuser=www-data\n"));
        assert!(files[4].1.contains("if [ \"${DB_CONNECTION:-pgsql}\" = \"sqlite\" ]; then"));
        assert!(needs_compose(&f));
    }

    #[test]
    fn node_and_wordpress_files() {
        let r = reader(&[("package.json", r#"{"scripts":{"build":"next build","start":"next start"},"dependencies":{"next":"15"},"engines":{"node":">=20"}}"#), ("pnpm-lock.yaml", ""), ("next.config.mjs", "export default { output: 'standalone' }")]);
        let f = packer_facts("node", None, false, false, false, &r);
        assert_eq!((f.package_manager, f.node_major.as_str(), f.next_standalone, f.db), ("pnpm", "20", true, "none"));
        let files = render_docker_setup(&f);
        assert!(files[0].1.contains("RUN corepack enable && pnpm install --frozen-lockfile\n"));
        assert!(files[0].1.ends_with("CMD [\"node\", \"server.js\"]\n"));
        assert_eq!(files[1].1, "# Generated by EnvKit Packer. Start with: docker compose up --build\nservices:\n  app:\n    build: .\n    ports:\n      - \"${APP_PORT:-3000}:3000\"\n");
        let r = reader(&[("package.json", r#"{"scripts":{"start":"node server.js"}}"#)]);
        let f = packer_facts("node", None, false, false, false, &r);
        assert!(render_docker_setup(&f)[0].1.ends_with("RUN npm install\nCOPY . .\nENV NODE_ENV=production PORT=3000 HOSTNAME=0.0.0.0\nEXPOSE 3000\nCMD [\"npm\",\"start\"]\n"));
        let w = packer_facts("wordpress", Some("8.2.1"), false, false, false, &reader(&[]));
        let files = render_docker_setup(&w);
        assert!(files[0].1.contains("FROM php:8.2-apache\n") && files[0].1.contains("install-php-extensions mysqli pdo_mysql gd intl zip exif opcache \\\n"));
        assert!(files[1].1.contains("      - uploads:/var/www/html/wp-content/uploads\n"));
        assert_eq!(container_port("wordpress"), 80);
    }

    #[test]
    fn preview_and_helpers() {
        assert_eq!(preview_diff(&[("a".into(), "x\ny\n".into())]), "diff --git a/a b/a\nnew file\n--- /dev/null\n+++ b/a\n@@ -0,0 +1,2 @@\n+x\n+y");
        assert_eq!(strip_php_comments("a // b\nc /* d */ e\n# f\nhttp://x"), "a \nc  e\n\nhttp://x");
        assert_eq!(node_major(Some(">=16"), None), "22");
        assert_eq!(node_major(None, Some("v20.11.0\n")), "20");
        assert_eq!(base64_lite::encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_lite::encode(&[0u8; 32]).len(), 44);
    }
}
