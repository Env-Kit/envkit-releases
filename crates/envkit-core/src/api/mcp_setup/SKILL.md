---
name: envkit
description: >-
  Manage the local EnvKit dev stack via its MCP server: list/start/stop
  and diagnose & repair services (nginx, apache, php-fpm, mysql/MariaDB, redis, memcached,
  postgres, Node, Go, Bun, Deno), add/remove sites, create/list/drop MySQL databases, read logs, switch
  PHP versions, and import from Laragon. Use when the user asks to start/stop a
  service, fix a service that won't start, add a project as a site, manage a local
  database, or inspect local sites/logs.
---

# EnvKit

EnvKit is a local dev stack (Windows and macOS). These tools are exposed by the
**envkit** MCP server (the EnvKit app must be running with "Allow AI apps to
control EnvKit" on in EnvKit → AI).

## When to use
- "start/stop/restart <service>" → `start_service` / `stop_service` / `restart_service`.
- "redis/memcached won't start" / "why did mysql fail" → `diagnose_service` first, then
  `repair_service` (pass `killConflicting: true` only after telling the user a
  process holding the port will be stopped).
- "why is my site / the stack broken?" → `doctor_site` (site `name`, or none for
  the whole stack); act on the failed checks' `fix` with the matching tool.
- "add this project / folder as a site" → `add_site` with the absolute `path`
  (optionally a `name`). It auto-detects the framework and provisions the .test
  host + SSL. The new site appears in the app immediately — no restart needed.
- "remove / unlink the <x> site" → `remove_site` (leaves the project files).
- "what sites do I have" / "show the nginx log" → `list_sites`, `list_logs`, `tail_log`.
- "create a database called <x>" → `create_database`; "list databases" →
  `list_databases`; "drop database <x>" → `drop_database` (mysql must be running).
- "use PHP 8.3" → `php_versions` then `set_default_php`.
- "scaffold a Laravel app" → `create_laravel_site`.
- "set up a WordPress site" → `create_wordpress_site` (downloads WordPress + creates its
  database; pass admin_user/admin_password/admin_email to finish the install as well).
- "new CodeIgniter app" → `create_codeigniter_site`; "set up / configure my CodeIgniter site"
  → `prepare_codeigniter_site` (writes its .env: base URL, database, Mailpit SMTP).
- "new Bedrock / Roots site" → `create_bedrock_site`; "set up my Bedrock site" → `prepare_bedrock_site`
  (writes a missing .env; an existing one is left alone and the lines to set come back).
- "new HydePHP / static docs site" → `create_hyde_site`; "set up my Hyde site" → `prepare_hyde_site`;
  `build_site` writes its static files to `_site/`.
- "create from my blueprint / zip template" → `list_blueprints` then `create_site_from_blueprint`
  (add admin_user/admin_password/admin_email to finish a WordPress blueprint's setup).
- "check the verification / password-reset mail" → `list_mail` (optional Mailpit search
  `query`, e.g. to:user@example.com) then `read_mail` (body + links). Mailpit must be running.
- "check the server / run this on my VPS / fix the nginx config on prod" → `ssh_list_servers`
  (only the servers the user allowed for AI tools), then `ssh_run` (one non-interactive command,
  no terminal, 60 s default timeout), `ssh_read_file`, `ssh_list_dir`, `ssh_write_file` (an
  existing file needs `overwrite: true`). Refused until the user turns on "Let AI tools use SSH
  servers" in EnvKit → AI and "Let AI tools use this server" on that server; a host key must be
  trusted in the app first. Say what you'll run or change before you do it: these can be
  production servers.
- "import my Laragon projects" → `laragon_detect`.
- "move from WampServer" → `wamp_detect` (then the app's Tools → Import from WampServer).
- "open / show EnvKit" / "bring up the EnvKit window" → `open_app` (optionally
  with a `page`: dashboard, sites, services, databases, logs, mailpit, tools,
  cron, ai, settings). If the tools aren't reachable at all, launch the app
  yourself first (see below).

## Guidance
- Call `status` first to ground yourself in the current service/site state.
- Prefer diagnosing before repairing; report the diagnosis to the user.
- Treat `repair_service` with `killConflicting`, `drop_database`, `remove_site`,
  and any `*_service`/`create_*` tool as state-changing — confirm intent for
  destructive actions before calling them.
- A command that deletes data (migrate:fresh, db:wipe, DROP DATABASE…) needs the user's yes
  whichever tool runs it. `run_artisan`, `tinker_eval`, `cron_save`, `cron_run`,
  `set_site_processes`, `start_site_process` and `restart_site_process` refuse the ones they
  recognize without `confirm: true`; ask for the others yourself.
- `AI_ACCESS_OFF` means the user has not allowed AI apps in (EnvKit → AI). Tell them, and
  don't look for another way in.
- `ssh_run` and `ssh_write_file` change real servers: tell the user the exact command or
  file first, read a file before overwriting it, and never look for another way in when an
  ssh_* call is refused — ask the user to allow it in EnvKit instead.
- Database tools target the running MySQL/MariaDB; if a call fails with a connect
  error, start the mysql service first (`start_service mysql`).

## If the envkit tools aren't available in this session
Do NOT fall back to reading EnvKit's source code or guessing — that won't
reflect the user's live machine. The MCP server runs INSIDE the EnvKit app, so
the usual cause is that the app isn't running. Launch it yourself, then retry:

**Windows** — try the default install path first; installs are relocatable, so
fall back to the uninstall registry entry:
```powershell
$exe = Join-Path $env:ProgramFiles 'EnvKit\EnvKit.exe'
if (-not (Test-Path $exe)) {
  $exe = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' |
    Where-Object DisplayName -eq 'EnvKit' |
    ForEach-Object { Join-Path $_.InstallLocation 'EnvKit.exe' } | Select-Object -First 1
}
Start-Process $exe
```

**macOS**: `open -a EnvKit`

EnvKit is single-instance: if it's already running (e.g. in the tray), launching
the exe again just focuses the existing window — always safe. After launching,
wait a few seconds and retry the tools. If they STILL fail, check in order:
1. "Allow AI apps to control EnvKit" is on in EnvKit → AI → Connect (ask the user to turn it on).
2. The client is connected: `claude mcp get envkit` should say "Connected".
3. **Restart this client** — most clients register MCP tools at startup, so a
   server connected mid-session only exposes its tools after a restart.
Once `mcp__envkit__status` (or equivalent) is callable, proceed normally. To
surface the app window later (it minimizes to the tray), call `open_app`.
