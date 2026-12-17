<div align="center">

<img src="brand/envkit-light.svg" alt="EnvKit logo" width="88" />

# EnvKit

**Your local stack, one place.**

A free local development environment for Windows, macOS and Linux: nginx or Apache, any
PHP version, MySQL, PostgreSQL, Redis and trusted `.test` HTTPS, from one desktop app.
A Laragon, XAMPP and Herd alternative. EnvKit 1.0 is out.

[![Release](https://img.shields.io/github/v/release/Env-Kit/envkit-releases?color=2dd4aa&label=release)](https://github.com/Env-Kit/envkit-releases/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Env-Kit/envkit-releases/total?color=0d9488)](https://github.com/Env-Kit/envkit-releases/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-0d9488)](#install)
[![Price](https://img.shields.io/badge/price-free-2563eb)](#install)
[![Docs](https://img.shields.io/badge/docs-envkit.net-2dd4aa)](https://envkit.net/docs)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/2ArBwMX8pV)
[![Ko-fi](https://img.shields.io/badge/support-Ko--fi-ff5e5b?logo=kofi&logoColor=white)](https://ko-fi.com/envkit)

**[Download for Windows](https://stats.envkit.net/d/win?c=gh-readme)** ·
**[Download for macOS](https://stats.envkit.net/d/mac?c=gh-readme)** ·
**[Download for Linux](https://stats.envkit.net/d/linux?c=gh-readme)** ·
[All platforms](https://envkit.net/download) ·
[Website](https://envkit.net) ·
[Docs](https://envkit.net/docs) ·
[Changelog](https://envkit.net/changelog)

<sub>🇮🇩 🇲🇾 Gratis, tanpa akun, tampilan dalam Bahasa Indonesia. Pengganti Laragon dan XAMPP:
<a href="https://stats.envkit.net/d/win?c=gh-readme-id">unduh untuk Windows</a> ·
<a href="https://envkit.net/id/alternatif-laragon">baca selengkapnya</a></sub>

<img src="art/dashboard.png" alt="The EnvKit dashboard: nine local sites served by nginx, PHP and Node.js, with every service running" width="880" />

</div>

EnvKit runs your whole PHP and Node stack as native processes, managed from a tray app.
No Docker, no WSL, no config files to hand-edit. Install it, pick your stack, and the
first-run wizard ends with a working site open in your browser over HTTPS.

Free, with no limit on sites and no upgrade popups. Moving from another tool? See how it
compares to [Laragon](https://envkit.net/laragon-alternative),
[Herd](https://envkit.net/herd-alternative),
[XAMPP](https://envkit.net/xampp-alternative),
[WampServer](https://envkit.net/wampserver-alternative),
[MAMP](https://envkit.net/mamp-alternative) and
[DDEV](https://envkit.net/ddev-alternative), or read the
[guide to local development on Windows in 2026](https://envkit.net/guides/best-local-development-environment-windows-2026).

## Features

### Sites, domains and HTTPS

- 🌐 **Automatic `.test` domains with trusted HTTPS.** Every site gets a hostname and a
  certificate from EnvKit's local CA, trusted by your browser with no warnings.
- 🧱 **Any kind of project.** Laravel, WordPress, Bedrock, CodeIgniter, plain PHP, and
  Node, React, Next.js, Vite and Angular dev servers, all served at `.test` over HTTPS with
  hot reload and a live view of the dev server's output.
- 🚀 **New projects in one step.** Start a Laravel, WordPress or Node project, clone a Git
  repo, or link a folder you already have.
- 🔗 **Site groups.** Keep related sites together, and switch any site off or put it to sleep
  when you don't need it.
- 🌍 **Share a site publicly.** One click gives a site a public `https://<name>.envkit.net`
  link to show a client or test a webhook, with a Stop button when you're done.
- 🔄 **Live reload.** Save a file and the browser refreshes, including your other open tabs
  after a WordPress admin or Laravel form save.

### PHP, Node and runtimes

- 🐘 **Multiple PHP versions, per site.** Run each site on its own PHP version, isolated
  from the others, with Xdebug switched on only when you want it.
- 🧰 **Your choice of web server.** nginx, Apache, Caddy or FrankenPHP, switched from
  Settings.
- 📦 **Node.js with nvm.** Per-project versions from `.nvmrc`, plus npm, pnpm, Yarn and Bun.
  Python, Go and Deno are one click away.
- 🧷 **Custom versions.** Need a version that isn't in the list? Type its number under
  the service's Settings → Custom version.
- 📄 **`envkit.json`.** Commit a project's required PHP extensions and `php.ini` values, with
  a per-developer `envkit.local.json` on top.

### Databases and services

- 🗄️ **One-click services.** MySQL/MariaDB (including MySQL 8), PostgreSQL, Redis, MongoDB,
  Memcached, Meilisearch, MinIO and Mailpit.
- 🧭 **Database admin built in.** phpMyAdmin, Adminer, pgAdmin for PostgreSQL and a Mongo
  web UI, opened already pointed at your local server.
- 📬 **Mail catcher.** Mailpit captures every email your app sends, with its own page in
  the app.
- 🛟 **Backups that respect your data.** Back up and restore a site's database from its
  page. A MySQL data folder that still has your databases in it is never re-initialized.

### Servers (SSH)

- 🖥️ **SSH terminal built in.** Save your servers with groups and a Staging or Production
  tag, import them from `~/.ssh/config`, and open each one in a tab.
- 📂 **A file panel that follows you.** The panel next to the terminal shows the folder
  you `cd` into, so you can open, upload and download files without a second app.
- 📋 **Paste a screenshot.** Ctrl+V (Cmd+V) in a server terminal uploads the image and types
  its path, so an AI agent running on the server can read it.
- 🔒 **AI access per server.** AI tools reach a server over MCP only when you allow it for
  that server.

Coming in the next update:

- **Split panes and tear-off tabs.** Split a tab right or down, drag panes around, pull a
  tab out into its own window, and type into several panes at once.
- **Server status bar.** CPU, memory, network, uptime and disk of the server under each pane.
- **Snippets and jump hosts.** Saved commands one click away, and servers reached through
  another server (`ssh -J`).

### Coming in the next update: Files and Secrets

- 🗂️ **Files.** A two-pane file manager for your servers over SFTP, FTP/FTPS and
  S3-compatible storage, with a connections sidebar, drag-and-drop upload and a transfer
  queue.
- 🔑 **Secrets.** API keys, tokens and database passwords per project and environment
  (Local, Staging, Production), encrypted on your computer with the key in the system
  credential store. Import and export `.env` files; AI tools and the CLI can't read them.
- ☕ **Java and Tomcat** as one-click services, and **Duplicate a site**: a separate copy with
  its own folder, database and address.

### Debugging and everyday tools

- 🩺 **Diagnose and self-heal.** Finds port conflicts, stale PIDs and broken configs and
  repairs them. If another program holds a port, EnvKit moves to a free one instead of
  failing.
- 🛰️ **Dumps and logs.** `dump()` output and every service's logs in one place.
- ⏰ **Scheduled tasks (Cron).** Run commands on a schedule, with templates for Laravel,
  Node and NestJS.
- 🔀 **Git panel per site.** Stage, commit, switch branches, fetch, pull and push, with Git
  and the GitHub CLI bundled.
- 📡 **Laravel Reverb.** One-click install, supervision and proxying of WebSockets per site,
  plus queue workers and the scheduler.
- 🧹 **Clean PATH.** `php`, `composer`, `node`, `mysql` and friends on your PATH, with
  competing stacks (Laragon, XAMPP, WAMP, MAMP, Herd) removed so nothing shadows them.

### App

- 🖥️ **One tray app for everything.** Dashboard, sites, services, databases, servers, logs,
  mail and cron, in light or dark.
- 🌏 **Six languages.** English, العربية, Deutsch, فارسی, Español and Bahasa Indonesia,
  with right-to-left layout where needed.
- 🔁 **Import from Laragon, XAMPP, WampServer and Laravel Herd.** Laragon projects come with
  their databases, in a guided detect-and-import flow.
- ⬆️ **Auto-update** on Windows, macOS and the Linux AppImage. Every update is
  signature-checked before it installs.

## AI integration (MCP)

EnvKit ships a built-in [Model Context Protocol](https://modelcontextprotocol.io/) server,
so an AI assistant can run your local stack for you. Turn it on in **Settings → AI** and
click **Set up AI clients**: EnvKit registers itself with Claude Code and Claude Desktop,
Codex, Cursor, Windsurf, VS Code, Zed, OpenCode, Gemini CLI and PhpStorm (via Junie).

Then just ask:

```
You: mysql won't start, fix it
AI:  → diagnose_service(mysql)    # port 3306 held by another process
     → repair_service(mysql)      # frees the port, fixes the config, starts it
     ✓ mysql is running

You: make a new Laravel site called shop with its own database
AI:  → create_laravel_site(shop)
     → create_database(shop)
     ✓ https://shop.test is ready
```

The server listens on `127.0.0.1` only, uses a bearer token, is off by default, and only
runs while EnvKit is open.

## Why EnvKit?

|                                   | **EnvKit** | Laravel Herd | Laragon | XAMPP |
|-----------------------------------|:----------:|:------------:|:-------:|:-----:|
| Windows, macOS **and** Linux      | ✅ | ❌ | ❌ | ✅ |
| Free, no license or paid tier     | ✅ | ❌ | ❌ | ✅ |
| nginx **and** Apache              | ✅ | ❌ | ✅ | ❌ |
| Per-site PHP version              | ✅ | ✅ | 🟡 | ❌ |
| Trusted local HTTPS               | ✅ | ✅ | ✅ | 🟡 |
| MySQL, PostgreSQL, Redis included | ✅ | 💲 | 🟡 | 🟡 |
| MongoDB                           | ✅ | ❌ | 🟡 | ❌ |
| Mail catcher                      | ✅ | 💲 | ❌ | 🟡 |
| Node / Next.js / Vite dev sites   | ✅ | 🟡 | 🟡 | ❌ |
| Import from Laragon (with databases) | ✅ | ❌ | — | ❌ |
| AI control via MCP                | ✅ | ✅ | ❌ | ❌ |
| Multi-language UI (with RTL)      | ✅ | ❌ | 🟡 | ❌ |
| Auto-update                       | ✅ | ✅ | 🟡 | ❌ |

<sub>✅ built in · 🟡 partial or via add-on · ❌ not available · 💲 paid tier. A best-effort
snapshot from late 2026; tell us if something is out of date.</sub>

## Install

### Windows

[Download the installer](https://stats.envkit.net/d/win?c=gh-readme) and run it.
Windows 10 or 11.

> [!NOTE]
> The installer and the programs it installs are signed with a Certum code-signing
> certificate. A newly signed app can still lack SmartScreen reputation, so Windows may
> warn on the first run. Click **More info → Run anyway**.

<details>
<summary>Install from PowerShell instead</summary>

```powershell
irm https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/install.ps1 | iex
```

Run the same command again any time to update.

</details>

### macOS (Apple Silicon)

```bash
curl -fsSL https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/install.sh | bash
```

Downloads the latest Mac build and opens it. Run it again
to update, or add `-s -- --uninstall` to remove EnvKit. macOS 12 or later on an M-series
Mac; Intel Macs are not supported.

<details>
<summary>Install with Homebrew instead</summary>

```bash
brew install --cask env-kit/tap/envkit
```

</details>

<details>
<summary>Install from the DMG instead</summary>

[Download the DMG](https://stats.envkit.net/d/mac?c=gh-readme), open it and drag
**EnvKit** to Applications. The app is signed and notarized by Apple, so it opens like any
other Mac app.

</details>

### Linux (x86_64)

[Download the AppImage](https://stats.envkit.net/d/linux?c=gh-readme), make it executable
and run it:

```bash
chmod +x EnvKit-*-x86_64.AppImage
./EnvKit-*-x86_64.AppImage
```

The AppImage updates itself from inside the app.

<details>
<summary>Install the .deb or .rpm instead</summary>

Every [release](https://github.com/Env-Kit/envkit-releases/releases/latest) also has a
`.deb` and an `.rpm`:

```bash
sudo apt install ./envkit_<version>_amd64.deb        # Debian, Ubuntu
sudo dnf install ./envkit-<version>-1.x86_64.rpm     # Fedora, RHEL
```

A `.deb` or `.rpm` install tells you when an update is out but doesn't install it: update
it with your package manager or a new download. The Linux packages are not GPG-signed;
compare a file's SHA-256 with the digest GitHub shows next to it on the release page.

</details>

Every release here carries all three platforms, and
[`/releases/latest`](https://github.com/Env-Kit/envkit-releases/releases/latest) is always
the current version.

## Quick start

1. **Open EnvKit.** The first-run wizard asks where you're coming from: **Load from
   Laragon** imports your projects and databases, **Start fresh** installs the stack you
   pick.
2. **Make your first site.** Pick a starter (a PHP or HTML page, a small Node server, or a
   new Laravel or Vite app) or link a folder you already have.
3. **Open it.** EnvKit serves it at `https://<name>.test` and opens your browser. If
   something blocks it (a busy port, an untrusted certificate, a stopped web server), the
   wizard says what and offers the fix.

Upgrading? Your sites, databases, certificates and settings carry over automatically.

## What's new

**EnvKit 1.0** ([full notes](https://github.com/Env-Kit/envkit-releases/releases/latest)) is
the first stable release of the new EnvKit, rebuilt from scratch, and it's free. It runs on
Windows, macOS and now Linux. On Windows, EnvKit's own programs are signed with a Certum
certificate (so Smart App Control no longer blocks them after an update), and the installer
no longer adds Microsoft Defender exclusions. Every release:
[envkit.net/changelog](https://envkit.net/changelog).

## Screenshots

<table>
  <tr>
    <td><img src="art/sites.png" alt="Sites: Laravel, WordPress, Next.js, Vite and Node projects, each at its own .test address" /><p align="center">Sites</p></td>
    <td><img src="art/site-detail.png" alt="A Laravel site's page: PHP and Node version, workers, scheduler, logs and backups" /><p align="center">Site detail</p></td>
  </tr>
  <tr>
    <td><img src="art/services.png" alt="Services: web servers, PHP, databases, caches and runtimes" /><p align="center">Services</p></td>
    <td><img src="art/cron.png" alt="Cron: scheduled tasks per site, in the light theme" /><p align="center">Cron (light theme)</p></td>
  </tr>
  <tr>
    <td><img src="art/servers.png" alt="Servers: an SSH session split into two panes, with the file panel and the server status bar" /><p align="center">Servers: SSH with split panes<br><sub>split panes and the status bar: next update</sub></p></td>
    <td><img src="art/files.png" alt="Files: a server's files over SFTP, with saved connections on the left" /><p align="center">Files over SFTP<br><sub>coming in the next update</sub></p></td>
  </tr>
  <tr>
    <td><img src="art/secrets.png" alt="Secrets: API keys and passwords per project and environment" /><p align="center">Secrets<br><sub>coming in the next update</sub></p></td>
    <td><img src="art/dashboard-light.png" alt="The dashboard in the light theme" /><p align="center">Dashboard (light theme)</p></td>
  </tr>
</table>

## What EnvKit changes on your system

EnvKit runs side by side with whatever you already have. It never replaces, modifies or
uninstalls PHP, Node, PostgreSQL or nginx installed on your machine; it keeps its own copies
in its data folder.

<details>
<summary>The full list (Windows)</summary>

- **No Microsoft Defender exclusions.** Since 1.0 the installer adds none, and the app adds
  none when it runs or downloads a tool. On every install and update the installer removes
  the exclusions older versions added for the install folder and 20 process names
  (`php.exe`, `node.exe`, `mysqld.exe` and others). The classic app's exclusions for the
  `services` and `tools` data folders are not removed yet.
- **Trusted certificates.** The local CA that signs your `.test` certificates, and the
  self-signed code-signing certificate the classic EnvKit builds used (removed on uninstall
  if this installer added it).
- **hosts file.** One `127.0.0.1 <site>.test` line per site, removed with the site.
- **PATH.** The bundled tools are added to your user PATH (or machine PATH if you choose)
  and kept in sync. Settings → Environment shows the exact folders and lets you opt out.
- **No Windows services, firewall rules or drivers.** Services run under EnvKit's own
  background process and stop when you quit the app. Portable stacks that hold the same
  ports (Laragon, XAMPP, WAMP) are stopped only while EnvKit installs something.

</details>

Everything EnvKit changes on Windows, macOS and Linux, what it connects to and what
telemetry sends: [envkit.net/security](https://envkit.net/security).

## Documentation

📖 **[envkit.net/docs](https://envkit.net/docs)**: install, sites, services, databases,
PHP versions, MCP, `envkit.json`, custom versions and translating the app. Putting a site
on a server: [envkit.net/deploy](https://envkit.net/deploy). Guides and news:
[envkit.net/blog](https://envkit.net/blog).

## Getting help

- **Questions and quick help:** [Discord](https://discord.gg/2ArBwMX8pV)
- **Bugs and feature requests:** [open an issue](https://github.com/Env-Kit/envkit-releases/issues/new)
  (search [existing issues](https://github.com/Env-Kit/envkit-releases/issues) first).
  Include your OS and version, the EnvKit version (Settings → Updates), what you did and
  what happened, and the relevant log lines if a service won't start.
- **Anything else:** [info@envkit.net](mailto:info@envkit.net)

## Support EnvKit

EnvKit is free, with no paid tier, and it's built by a small team. We put a lot of our own
time into it, and every month we also pay for the AI tools we build and test it with, the
code-signing certificates and the server behind site sharing.

If EnvKit saves you time, you can support it on **[Ko-fi](https://ko-fi.com/envkit)**. As a
thank-you, supporters unlock extra themes and app icons in the app, and get the Supporter
role on our [Discord](https://discord.gg/2ArBwMX8pV). The first goal, a real Windows
code-signing certificate, is done: since 1.0 EnvKit is signed with a Certum certificate.
Receipts go up on Discord.

<a href="https://ko-fi.com/envkit"><img src="https://img.shields.io/badge/Support%20EnvKit-Ko--fi-ff5e5b?logo=kofi&logoColor=white" alt="Support EnvKit on Ko-fi" /></a>

Free ways to help that matter just as much: star this repo, like EnvKit and write a short
review on [AlternativeTo](https://alternativeto.net/software/envkit/about/) (that's where
many people searching for a Laragon or XAMPP alternative find us), or leave a review on
[Trustpilot](https://www.trustpilot.com/evaluate/envkit.net).

## Team

- **Ziad Talaat** · [@zsnakeee](https://github.com/zsnakeee)
- **Kirlos Osama** · [@ker00sama-dev](https://github.com/ker00sama-dev)
- **Youssef Yasser** · [@7aWy11](https://github.com/7aWy11)

## License

EnvKit is **free to use** but **not open source**. All rights reserved. This repository
holds the releases, installers and documentation; the application source is private.

<div align="center">

<sub>EnvKit · <a href="https://envkit.net">envkit.net</a> · <a href="https://github.com/Env-Kit">Env-Kit</a></sub>

</div>
