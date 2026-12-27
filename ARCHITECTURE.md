# Architecture

EnvKit is a desktop app that runs a local web-development stack (web servers, PHP, databases, mail
catcher, runtimes) and serves projects at `https://<name>.test`. This page explains which programs
it is made of, how a request travels through them, and which part of the code may use which.

Read it before moving code or adding a feature. Sections marked **Today** describe the code as it
is; sections marked **Target** describe rules we are moving towards and do not fully meet yet.

## The programs

```mermaid
flowchart LR
  UI["Window<br/>React UI in a webview"] -->|"window.envkit"| BR["Bridge<br/>envkit-bridge.js"]
  BR -->|"Tauri command envkit_op"| SH["envkit-shell<br/>desktop"]
  SH -->|JSON-RPC| D["envkitd<br/>the daemon"]
  CLI["envkit<br/>command line"] -->|JSON-RPC| D
  MCPS["envkit-mcp<br/>MCP over stdio"] -->|JSON-RPC| D
  AI["AI clients"] -->|"MCP over loopback HTTP"| D
  D -->|owns| S["nginx, PHP, MySQL, Redis, ..."]
  D -->|"admin prompt"| H["envkit-helper<br/>privileged verbs"]
  H --> OS["hosts file, trust store, DNS rules"]
```

| Program | Source | Job |
|---|---|---|
| `envkitd` | `crates/envkitd` | The daemon. Owns every service it starts, all configuration and all state. One per data folder, held by a lock file. |
| `envkit-shell` | `desktop` | The window, tray and updater. Only a client: it starts the daemon when none answers. Closing the window never stops a service. |
| `envkit` | `crates/envkitd/src/bin/envkit.rs` | The command line. Also a client, and starts the daemon when needed. |
| `envkit-mcp` | `crates/envkitd/src/bin/envkit-mcp.rs` | MCP over stdio for AI assistants. The daemon also serves the same tools over loopback HTTP with a bearer token. Both answer only while AI access is on. |
| `envkit-helper` | `crates/envkit-helper` | The only program of ours that runs as administrator/root. Short-lived; accepts a fixed list of verbs. Outside it, only these run with such rights: on Windows, installers from others (Visual C++ runtime, nvm-windows) and the script that switches back to the old app; on macOS, the DNS cache flush. |

Two library crates sit under them:

- `crates/envkit-core`: the engine. Nearly all behaviour lives here.
- `crates/envkit-platform`: questions to the operating system (ports, processes, network
  interfaces) behind the `Platform` trait, with one implementation per OS.

Allowed crate dependencies, which hold today:

```
envkit-shell -> envkitd (client), envkit-core, envkit-platform
envkitd      -> envkit-core, envkit-platform
envkit-core  -> envkit-platform, envkit-helper (its validation rules only)
envkit-helper -> envkit-platform
```

## The folders of this repository

| Folder | What it holds |
|---|---|
| `crates/` | The engine and its programs (Rust): a workspace with one lock file |
| `desktop/` | The window, tray and updater (Rust, Tauri): a workspace of its own, with its own lock file |
| `ui/` | The pages the window shows (React, TypeScript) |
| `shared/` | TypeScript types and rules that do not depend on React |
| `assets/` | Pictures of the app icons that the pages show. The icons of the app itself are in `desktop/icons` |
| `packaging/` | Installers: `build.mjs`, the settings for each system, the licence texts they contain. Its [README](packaging/README.md) says what only official releases use |
| `scripts/` | Checks that CI runs too, and the scripts that make the animations and tray icons |
| `docs/` | How to build, how to install a version that EnvKit does not list, and why things are as they are (`docs/decisions`) |
| `art/`, `brand/` | Pictures for the README, and the logo. Not part of the app |

This repository was called `envkit-releases` until December 2026. Installed apps, package managers and many addresses in
the code still use that name, and GitHub sends them here. A new repository with the old name would break that, so never
create one.

`install.ps1`, `install.sh` and `support.json` are read from here by the website and by installed apps. Keep their names and their place.

## One request, end to end

Example: the user changes a setting of a site.

1. A React component calls `envkit.<area>.<method>()`. The type is `EnvKitAPI` in
   `shared/ipc.ts`.
2. `desktop/bridge/envkit-bridge.js` maps that call to an **operation** name and parameters, and
   calls the Tauri command `envkit_op`.
3. The shell forwards it to the daemon as JSON-RPC 2.0, one JSON object per line, over a unix
   socket in `<data>/run` or a named pipe on Windows.
4. `ops::dispatch` in `envkit-core/src/api/ops.rs` runs it. The window, the CLI and MCP all end here,
   so behaviour belongs in the engine and never in a client.
5. The engine updates the config, renders every web-server file again, asks the web server to check
   the result (`nginx -t`, `caddy validate`, `httpd -t`) and reloads. If the check or the reload
   fails, the previous config is restored (`Engine::apply_and_reload`).
6. The reply is a value or `{ code, message }`. State changes are also pushed as `Event`s to every
   connection that called `subscribe`.

Some operations are not open to every client: the SSH section and the secrets vault answer only a
connection that proved it is the window (`shell.hello` with the window token). MCP sees a curated
list of tools, never the whole operation registry.

## The data folder

EnvKit keeps its own files in one folder (`ENVKIT_DATA_DIR` overrides it; `base/paths.rs` and
`app/data_dir.rs` resolve it). Outside it are only system entries (hosts, trust store, DNS, PATH),
secrets in the OS credential store, files in the user's projects, and what the installers of others
put into the system (Visual C++ runtime, nvm-windows, the pgvector package on Linux).

| Path | Content |
|---|---|
| `config.toml` | Settings and per-service sections. Edited key by key, so comments and unknown keys survive. |
| `sites.json` | One object per site. Fields this build does not know are kept. |
| `services/<id>/<version>/` | Installed services. `services/manifest.json` records the active version of each. |
| `conf/` | Rendered service configuration. Never edit by hand: it is rebuilt from templates. |
| `certs/` | The local certificate authority and the sites' certificates. Holds private keys. |
| `logs/`, `run/` | Logs; the socket, the lock and pid files. |

## Inside `envkit-core`

The modules are grouped in folders, one per area. `node scripts/check-layers.mjs --table` prints how
many lines each one has, without tests.

| Folder | What it holds | Start reading at |
|---|---|---|
| `base/` | Atomic writes, locks, processes, HTTP client, secret store | `atomic.rs`, `process.rs` |
| `os/` | Hosts file, trust store, local DNS, PATH, elevation | `system_windows.rs`, `system_macos.rs`, `system.rs` (Linux) |
| `settings/` | Settings, sites, service manifests | `config.rs`, `manifest.rs` |
| `services/` | Supervisor, installer, catalogs, web-server renderers, PHP, runtimes | `supervisor.rs`, `installer.rs`, `render.rs` |
| `databases/` | Databases, users, snapshots, upgrades, browsers | `db.rs` |
| `sites/` | Frameworks, project setup, workers, logs, mail, Git, backups, cron | `framework.rs`, `project_plan.rs` |
| `importing/` | Import from Laragon, XAMPP, WampServer, Herd | `importers.rs` |
| `sharing/` | Public sharing through Cloudflare tunnels | `share_local.rs` |
| `remote/` | SSH, remote files | `ssh/mod.rs`, `vfs/mod.rs` |
| `ai/` | Answers and bots that use the user's own AI client | `aiops.rs` |
| `app/` | Updates, data-folder moves, telemetry, vault | `updates.rs`, `telemetry.rs` |
| `engine/` | `Engine`: ties all of the above together | `mod.rs` |
| `api/` | Operation registry and MCP tools | `ops.rs`, `mcp_tools.rs`, `mcp_setup.rs` |

Services are mostly data: a TOML manifest per service in `crates/envkit-core/manifests/` (Linux at
the top level, `macos/` and `windows/` below it) says how to start it, when it is ready and how to
stop it. The supervisor runs one task per service and serialises its commands.

### Target: who may use whom

A module may use its own folder and the folders on lower rows, never a higher one:

```
4  api
3  engine
2  databases   sites   importing   sharing   remote   ai   app
1  services
0  settings  ->  os  ->  base       (left may use right)
```

Folders on row 2 are siblings. They do not reach into each other: shared code moves down, and
`engine` joins them.

### Today: how far we are

Some links still point the wrong way. They are listed in `scripts/layers-baseline.json`, and
`scripts/check-layers.mjs` fails in CI when a new one appears. The list may only get shorter.
Three causes explain many of them:

1. **Small helpers in the wrong place.** `http_client`, `pid_file`, `config` and `manifest` use
   functions that live in `site_icon`, `supervisor` and `installer`.
2. **Renderers that know every feature.** `render`, `apache` and `caddy` each ask `octane`,
   `reverb`, `live_reload`, `share_render` and others for their part of a site's file. A plain
   "what this site needs" structure, filled in above them, removes these links.
3. **Features that import `ops`** for its error type and operation definition. Both belong in
   `base`.

When you remove a link, run the script with `--update` in the same change.

Some files are far longer than the 800 lines we allow for new ones. The largest is `engine/mod.rs`, with
about 20,000 lines. It gets shorter step by step: whoever works on a part of it moves that part to its
own file first, in a separate pull request.

## The interface

`ui` is React and TypeScript, built by Vite into five pages: the main window, the tray
panel, the log window, the SSH window and the files window.

| Folder in `ui/src` | Holds |
|---|---|
| `pages/` | One file per route, with a folder for its parts |
| `components/` | Pieces used by more than one page. Basic controls are in `components/ui/primitives.tsx` |
| `lib/` | API handle (`envkit.ts`), shared state (`store.tsx`), translations, pure helpers |
| `shared/` (repository root) | Types and rules shared with other programs. `ipc.ts` is the API contract |

Rules:

- Imports go `pages -> components -> lib -> shared`. The same script checks this; the links
  that do not follow it yet are in the same list.
- Read service status from the store. Do not add a status poll to a component.
- Every recurring timer or animation stops while the window is hidden.
- Every visible text goes through the translations, and every bundled language has the same keys.

## Rules that protect users' data

Each of these exists because breaking it caused a real failure.

- **A failed check means "unknown".** If a port or process probe fails, never read it as "free" or
  "not running" (`ProbeError` in `envkit-platform`).
- **Rebuild, don't patch.** Service configuration is rendered from a template and written
  atomically.
- **Ask databases to shut down.** Killing is the last step after a time limit, and a start waits
  for a stop that is still running.
- **Only touch what is ours.** EnvKit signals a process, or removes a hosts line, certificate or
  PATH entry, only after checking that it created it.
- **Services are not installed unchecked.** The installer compares each archive with a known
  SHA-256. The remote catalog is signed and can only add versions.
- **The helper trusts nobody.** It checks every argument again. Some things it can't know, such as who made a certificate
  with EnvKit's name ([SECURITY.md](SECURITY.md#known-limits)). A new privileged action is a new
  narrow verb, never a general "run this" command.

## Talking to our servers

Local work needs none of these services.

| Service | Used for | In a build you make yourself |
|---|---|---|
| Release feed and catalog on GitHub | Updates, new service versions | The built-in catalog works. Updates are off, and the remote catalog is refused, because your build does not have our public keys |
| Share broker | `<name>.envkit.net` links | Off: it needs the release secret |
| Statistics (`stats.envkit.net`) | Usage and error reports (`app/telemetry.rs`, `app/error_report.rs`) | Off unless `ENVKIT_TELEMETRY_FORCE=1` (error reports also need `ENVKIT_ERROR_REPORT_FORCE=1`) |
| The same server, on your click | Ratings, poll votes and suggestions (`app/feedback.rs`, `app/analytics.rs`) | Off. They follow the statistics switch |
| `stats.envkit.net/public/support` | The numbers on the Ko-fi card; `support.json` on GitHub when it does not answer (`app/analytics.rs`) | Not called. It follows the statistics switch |
| `stats.envkit.net/public/supporter/verify` | Checks a supporter's email address, only after a click (`app/supporter.rs`) | Also called |

The support call sends nothing about you or the computer. The supporter check sends the email
address you type (the one you used on Ko-fi) and a random id of this installation, because one address
unlocks three installations. The address is not saved on your computer; a hash of it is, inside the proof our server
sends back.

`ENVKIT_APP_SECRET` is set at build time for official releases only. In an official build, statistics are on
by default; Settings → General → About or `ENVKIT_NO_TELEMETRY=1` turns them off.

Services and tools are downloaded from our copies on GitHub or from the project that makes them. The
addresses are in `crates/envkit-core/catalog.toml`.

## Where to put a change

| You want to | Go to |
|---|---|
| Add an operation | Definition and handler in `api/ops.rs`, behaviour in the area's module, then the bridge and `shared/ipc.ts` |
| Add a service | A manifest in `crates/envkit-core/manifests/`, then its catalog entry |
| Change a generated web-server file | `services/render.rs` (nginx), `services/apache.rs`, `services/caddy.rs` (Caddy and FrankenPHP). Check all of them |
| Ask the OS something new | A method on `Platform`, for all three systems |
| Do something as administrator | A verb in `envkit-helper` |
| Change a page | `ui/src/pages/<page>` |

## Where the code came from

EnvKit was an Electron app until 1.0. That code is not here. Many comments in the Rust code still say
"Electron's `<file>`" or name old folders. They are history, not paths in this repository, and are being replaced by the
reason itself. "Classic" means that Electron app. A number such as `#214` or `envkit-releases#214` is an issue of this
repository; the few above 279 are from our old private one. `app/migration.rs` and the `electron-*` test
fixtures stay, because people still update from those versions.
